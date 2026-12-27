// Offline checks of the lost-GPU recovery (gpuloss.ts) and its WebGL side (webgl.ts): the device
// state word the program's d3d9 reads goes LOST, then NOT_RESET once the page has a new device,
// and the page waits for the program's Reset (DEVICE_OK) or reloads; command buffers are dropped
// meanwhile; a WebGL context restored without a journal forgets the lost context's objects.
// Run: third_party/node22/bin/node web/gpuloss_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

globalThis.location = { search: "", href: "http://x/?exe=halo_prog" };
const dir = mkdtempSync(join(tmpdir(), "gpuloss-test-"));
const ts = async (name, fix = (c) => c) => {
  const src = readFileSync(new URL(`./${name}.ts`, import.meta.url), "utf8");
  const { code } = await transformWithOxc(src, `${name}.ts`, { lang: "ts" });
  writeFileSync(join(dir, `${name}.js`), fix(code));
};
await ts("gpuloss");
await ts("runningtime"); // gpuloss.ts: the page's running time (RunningTime, afterRunning)
await ts("webgl");
await ts("gamma"); // webgl.ts: the present through a gamma ramp (gamma.ts)
writeFileSync(join(dir, "screen.js"), "export function setGameSize() {}\n");
await ts("gljournal");
await ts("envname"); // webgl.ts: ?env. flags (envname.ts)
await ts("readpixels"); // webgl.ts: ReadPixels into wasm memory (readpixels.ts)
const { GpuLoss, DEVICE_OK, DEVICE_LOST, DEVICE_NOT_RESET, POLL, watchWebGpu, verifyWebGL, verifyWebGpu, showGpuBlocked, REJECTED, watchRestore } = await import(join(dir, "gpuloss.js"));

// ---- a fake environment: time moves by hand, intervals run when it does
function env({ running = true, reloads = [] } = {}) {
  const e = {
    t: 0, logs: [], reloaded: [], timers: new Map(), next: 1, running, stored: reloads,
    log: (s) => e.logs.push(s),
    reload: (notice, params) => e.reloaded.push({ notice, params }),
    now: () => e.t,
    hideCount: 0, // runningtime.ts hideCounter: a test's hides by hand
    hides: () => e.hideCount,
    setInterval: (f, ms) => { const id = e.next++; e.timers.set(id, { f, ms, due: e.t + ms }); return id; },
    clearInterval: (id) => e.timers.delete(id),
    reloads: { get: () => e.stored, set: (t) => (e.stored = t) },
  };
  e.running = () => running;
  e.setRunning = (r) => (running = r);
  e.advance = async (ms) => {
    const end = e.t + ms;
    while (true) {
      let first;
      for (const [id, tm] of e.timers) if (tm.due <= end && (!first || tm.due < first[1].due)) first = [id, tm];
      if (!first) break;
      e.t = first[1].due;
      first[1].due += first[1].ms;
      first[1].f();
      await new Promise((r) => setImmediate(r));
    }
    e.t = end;
    await new Promise((r) => setImmediate(r));
  };
  return e;
}
const flush = () => new Promise((r) => setImmediate(r));
const word = () => new Uint32Array(new SharedArrayBuffer(4));

// 1. In place: LOST while recreating, NOT_RESET once there's a device, OK by the program.
{
  const e = env(), g = new GpuLoss(e), w = word();
  g.attach(w);
  assert.equal(g.dropping(), false);
  let made;
  const done = g.lost("WebGPU device", () => new Promise((ok) => (made = ok)));
  assert.equal(Atomics.load(w, 0), DEVICE_LOST);
  assert.equal(g.dropping(), true, "buffers for the lost device are dropped");
  made(true);
  await flush();
  assert.equal(Atomics.load(w, 0), DEVICE_NOT_RESET);
  assert.equal(g.dropping(), true);
  await e.advance(3000);
  Atomics.store(w, 0, DEVICE_OK); // the program's Reset
  await e.advance(200);
  await done;
  assert.equal(g.outcome, "in-place");
  assert.equal(g.dropping(), false);
  assert.deepEqual(e.reloaded, []);
}

// 2. The no-Reset fallback is by progress: only a program that keeps polling (RESET_POLLS
// TestCooperativeLevel/Present calls) through RESET_MS of running time is reloaded. Hidden and
// frozen time don't count; a slow poller isn't reloaded before its polls; an idle one never.
{
  const e = env({ running: false }), g = new GpuLoss(e), w = word();
  g.attach(w);
  const poll = (n) => Atomics.add(w, 0, n * POLL); // (d3d9 note_poll)
  const done = g.lost("WebGPU device", async () => true);
  await flush();
  assert.equal(Atomics.load(w, 0), DEVICE_NOT_RESET);
  poll(GpuLoss.RESET_POLLS * 2);
  await e.advance(GpuLoss.RESET_MS * 2);
  assert.deepEqual(e.reloaded, [], "hidden time doesn't count");
  e.setRunning(true);
  // A freeze: the clock jumps a minute between two checks (timers don't catch up: one fires);
  // at most STEP_MS of it counts (runningtime.ts RunningTime).
  e.t += 60_000;
  for (const tm of e.timers.values()) tm.due = e.t;
  await e.advance(100);
  assert.deepEqual(e.reloaded, [], "frozen time doesn't count");
  await e.advance(GpuLoss.RESET_MS);
  assert.equal(e.reloaded.length, 1, "polling, running, no Reset: reloaded");
  await done;
  assert.equal(g.outcome, "reload");
}
{
  // Slow but polling: past RESET_MS, but not yet RESET_POLLS polls.
  const e = env(), g = new GpuLoss(e), w = word();
  g.attach(w);
  const done = g.lost("WebGPU device", async () => true);
  await flush();
  for (let i = 0; i < 40; i++) {
    Atomics.add(w, 0, 5 * POLL);
    await e.advance(1000);
  }
  assert.ok(Atomics.load(w, 0) >>> 8 < GpuLoss.RESET_POLLS);
  assert.deepEqual(e.reloaded, [], "a slow poller isn't reloaded before RESET_POLLS polls");
  // Its Reset comes late: in place (the state byte decides, whatever the count).
  Atomics.store(w, 0, DEVICE_OK);
  await e.advance(200);
  await done;
  assert.equal(g.outcome, "in-place");
  assert.equal(g.dropping(), false);
}
{
  // Idle (no d3d9 calls: paused, waiting for focus): waited for, however long.
  const e = env(), g = new GpuLoss(e), w = word();
  g.attach(w);
  void g.lost("WebGPU device", async () => true);
  await flush();
  await e.advance(10 * 60_000);
  assert.deepEqual(e.reloaded, []);
  // The state byte is what dropping reads, not the polls above it.
  Atomics.store(w, 0, DEVICE_OK + 7 * POLL);
  assert.equal(g.dropping(), false);
}

// 3. Recreation fails: reload with the fallback; never answers: reload after RECREATE_MS.
{
  const e = env(), g = new GpuLoss(e);
  g.attach(word());
  await g.lost("WebGPU device", async () => false, { d3d9: "gl" });
  assert.deepEqual(e.reloaded[0].params, { d3d9: "gl" });
  const e2 = env(), g2 = new GpuLoss(e2);
  g2.attach(word());
  const done = g2.lost("WebGPU device", () => new Promise(() => {}), { d3d9: "gl" });
  await e2.advance(GpuLoss.RECREATE_MS + 10);
  await done;
  assert.deepEqual(e2.reloaded[0]?.params, { d3d9: "gl" });
}

// 3b. A second loss while the first is handled (issue 502): during the DEVICE_NOT_RESET wait, and
// just after the program's Reset (before the page's next poll), and while recreating. Each time the
// program is told at once (DEVICE_LOST, buffers dropped) and the page makes a device again; it
// never leaves the program drawing on the dead one.
{
  const e = env(), g = new GpuLoss(e), w = word();
  g.attach(w);
  let made = 0;
  const recreate = async () => (made++, true);
  const first = g.lost("WebGPU device", recreate);
  await flush();
  assert.equal(Atomics.load(w, 0), DEVICE_NOT_RESET);
  // The new device is lost too while the program hasn't reset yet.
  void g.lost("WebGPU device", recreate);
  assert.equal(Atomics.load(w, 0), DEVICE_LOST, "a loss during DEVICE_NOT_RESET reaches the program");
  assert.equal(g.dropping(), true);
  await e.advance(200);
  await first;
  await flush();
  assert.equal(made, 2, "a second device is made");
  assert.equal(Atomics.load(w, 0), DEVICE_NOT_RESET);
  // The program resets; the device is lost again before the page's next 100 ms check.
  Atomics.store(w, 0, DEVICE_OK);
  void g.lost("WebGPU device", recreate);
  assert.equal(Atomics.load(w, 0), DEVICE_LOST, "a loss just after Reset reaches the program");
  await e.advance(200);
  await flush();
  assert.equal(made, 3);
  assert.equal(Atomics.load(w, 0), DEVICE_NOT_RESET);
  Atomics.store(w, 0, DEVICE_OK);
  await e.advance(200);
  assert.equal(g.outcome, "in-place");
  assert.equal(g.dropping(), false);
  assert.deepEqual(e.reloaded, []);
}
{
  // Lost again while the page is still recreating: the first device isn't handed to the program.
  const e = env(), g = new GpuLoss(e), w = word();
  g.attach(w);
  let made;
  let asked = 0;
  const recreate = () => (asked++, new Promise((ok) => (made = ok)));
  const done = g.lost("WebGPU device", recreate);
  void g.lost("WebGPU device", recreate);
  assert.equal(Atomics.load(w, 0), DEVICE_LOST);
  made(true);
  await flush();
  assert.equal(asked, 2, "the second loss makes a device again");
  assert.equal(Atomics.load(w, 0), DEVICE_LOST, "not NOT_RESET on the device lost meanwhile");
  made(true);
  await flush();
  assert.equal(Atomics.load(w, 0), DEVICE_NOT_RESET);
  Atomics.store(w, 0, DEVICE_OK);
  await e.advance(200);
  await done;
  assert.equal(g.outcome, "in-place");
}

// 4. No word (no Direct3D 9 device): reload at once; past MAX_RELOADS lately: stop.
{
  const e = env(), g = new GpuLoss(e);
  let asked = false;
  assert.equal(g.dropping(), false);
  await g.lost("WebGL context", async () => (asked = true));
  assert.equal(asked, false);
  assert.equal(e.reloaded.length, 1);
  assert.equal(g.dropping(), true, "no frames on the dead device while the page reloads");
  assert.equal(e.stored.length, 1);
  const now = Date.now();
  const e2 = env({ reloads: [now - 1000, now - 2000, now - 3000] }), g2 = new GpuLoss(e2);
  await g2.lost("WebGL context", async () => true);
  assert.equal(g2.outcome, "stopped");
}

// 4b. watchWebGpu: destroy() is no crash; a crash asks for a new device (again while there's
// none), takes one with the program's features, and watches it in turn; one without: reload on GL.
{
  const lostDevice = (reason) => { let lose; const d = { lost: new Promise((r) => (lose = () => r({ reason, message: "" }))) }; d.lose = lose; return d; };
  const e = env(), g = new GpuLoss(e), w = word();
  g.attach(w);
  const used = [];
  const fresh = lostDevice("unknown");
  const answers = [undefined, { device: fresh, features: ["texture-compression-bc"], lost: false }];
  let asked = 0;
  const request = async () => (asked++, answers.shift());
  const destroyed = lostDevice("destroyed");
  watchWebGpu(destroyed, ["texture-compression-bc"], request, () => {}, (d) => used.push(d), g, 1, async () => ({ ok: true, why: "" }));
  destroyed.lose();
  await flush();
  assert.equal(asked, 0, "a destroy() is not recovered");
  assert.equal(Atomics.load(w, 0), DEVICE_OK);
  const crashed = lostDevice("unknown");
  watchWebGpu(crashed, ["texture-compression-bc"], request, () => {}, (d) => used.push(d), g, 1, async () => ({ ok: true, why: "" }));
  crashed.lose();
  for (let i = 0; i < 20 && !used.length; i++) await new Promise((r) => setTimeout(r, 5));
  assert.deepEqual(used, [fresh]);
  assert.equal(asked, 2);
  assert.equal(Atomics.load(w, 0), DEVICE_NOT_RESET);
  Atomics.store(w, 0, DEVICE_OK);
  await e.advance(200);
  // The new device is watched too; this time the adapter lacks BC.
  const e2 = env(), g2 = new GpuLoss(e2);
  g2.attach(word());
  const noBc = { device: lostDevice("unknown"), features: [], lost: false };
  const crashed2 = lostDevice("unknown");
  watchWebGpu(crashed2, ["texture-compression-bc"], async () => noBc, () => {}, () => assert.fail("used"), g2, 1, async () => ({ ok: true, why: "" }));
  crashed2.lose();
  for (let i = 0; i < 50 && !e2.reloaded.length; i++) await new Promise((r) => setTimeout(r, 5));
  assert.deepEqual(e2.reloaded[0]?.params, { d3d9: "gl" });
}

// 4c. A backend is checked before it's declared ready: Chrome's 3D block (a null WebGL 2 context
// with "Web page caused context loss and was blocked"; no WebGPU adapter) and a context that
// doesn't draw fail; with no backend left the page says so (gpu-blocked), once, and doesn't reload.
{
  const canvasWith = (ctx, creationError) => {
    const handlers = {};
    return {
      addEventListener: (k, f) => (handlers[k] = f),
      getContext: () => {
        if (creationError) handlers.webglcontextcreationerror?.({ statusMessage: creationError });
        return ctx;
      },
    };
  };
  const glReading = (px, lost = false) => ({
    COLOR_BUFFER_BIT: 0x4000, RGBA: 0x1908, UNSIGNED_BYTE: 0x1401,
    isContextLost: () => lost, clearColor() {}, clear() {}, getExtension: () => null,
    readPixels: (x, y, w, h, f, t, out) => out.set(px),
  });
  const blocked = verifyWebGL(() => canvasWith(null, "Web page caused context loss and was blocked"));
  assert.equal(blocked.ok, false);
  assert.match(blocked.why, /blocked/);
  assert.equal(verifyWebGL(() => canvasWith(glReading([51, 102, 153, 255]))).ok, true);
  assert.equal(verifyWebGL(() => canvasWith(glReading([255, 255, 255, 255]))).ok, false, "a context that doesn't draw");
  assert.equal(verifyWebGL(() => canvasWith(glReading([51, 102, 153, 255], true))).ok, false, "lost when made");

  const gpuDev = (map, px) => ({
    lost: new Promise(() => {}),
    createTexture: () => ({ createView: () => ({}), destroy() {} }),
    createBuffer: () => ({ mapAsync: map, getMappedRange: () => new Uint8Array(px).buffer, unmap() {}, destroy() {} }),
    createCommandEncoder: () => ({ beginRenderPass: () => ({ end() {} }), copyTextureToBuffer() {}, finish: () => ({}) }),
    queue: { submit() {} },
  });
  assert.equal((await verifyWebGpu(gpuDev(() => Promise.resolve(), [51, 102, 153, 255]))).ok, true);
  assert.equal((await verifyWebGpu(gpuDev(() => Promise.resolve(), [0, 0, 0, 0]))).ok, false);
  // (No read-back in time: section 9, on a clock moved by hand.)

  const added = [];
  const doc = {
    getElementById: (id) => added.find((n) => n.id === id) ?? null,
    createElement: () => ({ style: {}, setAttribute() {} }),
    body: { appendChild: (n) => added.push(n) },
  };
  const samples = [];
  showGpuBlocked(blocked.why, (x) => samples.push(x), doc);
  showGpuBlocked(blocked.why, (x) => samples.push(x), doc);
  assert.equal(added.length, 1);
  assert.match(added[0].textContent, /turned off 3D graphics for this site/);
  assert.deepEqual(samples.map((x) => x.kind), ["gpu-blocked"]);

  // A recovery's new device that doesn't draw is no recovery: reload (on WebGL).
  const e3 = env(), g3 = new GpuLoss(e3);
  g3.attach(word());
  let lose;
  const crashed = { lost: new Promise((r) => (lose = r)) };
  const fresh = { device: { lost: new Promise(() => {}) }, features: [], lost: false };
  watchWebGpu(crashed, [], async () => fresh, () => {}, () => assert.fail("used"), g3, 1, async () => ({ ok: false, why: "read back 0,0,0,0" }));
  lose({ reason: "unknown" });
  for (let i = 0; i < 50 && !e3.reloaded.length; i++) await new Promise((r) => setTimeout(r, 5));
  assert.deepEqual(e3.reloaded[0]?.params, { d3d9: "gl" });
}

// 4d. watchRestore: a context lost and not back within its time (the page's running time) is the
// last resort; one that comes back isn't, nor one that comes back as the page shows or wakes.
{
  const fake = () => { const h = {}; return { h, addEventListener: (k, f) => ((h[k] ??= []).push(f)) }; };
  const fire = (c, k) => c.h[k].forEach((f) => f({}));
  const a = fake(), ea = env();
  let timedOut = 0;
  watchRestore(a, "WebGL context", 1000, () => timedOut++, ea);
  fire(a, "webglcontextlost");
  await ea.advance(750);
  assert.equal(timedOut, 0);
  await ea.advance(250);
  assert.equal(timedOut, 1, "not restored: the last resort");
  assert.equal(ea.timers.size, 0);
  const b = fake(), eb = env();
  watchRestore(b, "WebGL context", 1000, () => timedOut++, eb);
  fire(b, "webglcontextlost");
  await eb.advance(500);
  fire(b, "webglcontextrestored");
  assert.equal(eb.timers.size, 0, "restored: the wait stops");
  await eb.advance(5000);
  assert.equal(timedOut, 1, "restored in time: nothing");
  // Lost in the background (hidden), then a freeze: back as the page wakes, no reload.
  const c = fake(), ec = env({ running: false });
  watchRestore(c, "WebGL context", 1000, () => timedOut++, ec);
  fire(c, "webglcontextlost");
  await ec.advance(60_000);
  ec.setRunning(true);
  ec.t += 300_000;
  for (const tm of ec.timers.values()) tm.due = Math.max(tm.due, ec.t);
  await ec.advance(100);
  fire(c, "webglcontextrestored");
  await ec.advance(5000);
  assert.equal(timedOut, 1, "hidden and frozen time isn't the restore's");
  // Lost twice: one wait, from the second loss.
  const d = fake(), ed = env();
  watchRestore(d, "WebGL context", 1000, () => timedOut++, ed);
  fire(d, "webglcontextlost");
  await ed.advance(750);
  fire(d, "webglcontextlost");
  assert.equal(ed.timers.size, 1);
  await ed.advance(750);
  assert.equal(timedOut, 1, "timed from the second loss");
  await ed.advance(250);
  assert.equal(timedOut, 2);
}

// 5. webgl.ts: a context lost and restored without a journal (a d3d9 program: CoreProfile turns
// it off) tells gpuloss.ts, and forgets the lost context's objects.
{
  const calls = [];
  const handlers = {};
  const gl = new Proxy({}, {
    get: (_, k) => (k in gl0 ? gl0[k] : (...a) => { calls.push([k, ...a]); return null; }),
  });
  let n = 0;
  const gl0 = { createBuffer: () => ({ buffer: ++n }), getExtension: () => null };
  const canvas = { getContext: () => gl, addEventListener: (k, f) => (handlers[k] = f), width: 0, height: 0, style: {} };
  // (verifyWebGL's scratch canvas: one that draws, unless `blocked`.)
  let blocked = false;
  const scratch = () => {
    const h = {};
    return {
      style: {}, setAttribute() {}, addEventListener: (k, f) => (h[k] = f),
      getContext: () => {
        if (blocked) { h.webglcontextcreationerror?.({ statusMessage: "Web page caused context loss and was blocked" }); return null; }
        return { COLOR_BUFFER_BIT: 1, RGBA: 1, UNSIGNED_BYTE: 1, isContextLost: () => false, clearColor() {}, clear() {}, getExtension: () => null, readPixels: (x, y, w, h2, f, t, out) => out.set([51, 102, 153, 255]) };
      },
    };
  };
  const shown = [];
  globalThis.document = {
    visibilityState: "visible", createElement: scratch,
    getElementById: (id) => shown.find((n) => n.id === id) ?? null,
    body: { appendChild: (n) => shown.push(n) },
  };
  globalThis.sessionStorage = { getItem: () => null, setItem() {} };
  globalThis.performance ??= { now: () => Date.now() };
  const { gpuLoss } = await import(join(dir, "gpuloss.js"));
  const w = word();
  gpuLoss().attach(w);
  const { WebGL } = await import(join(dir, "webgl.js"));
  const mem = new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true });
  const logs = [];
  const webgl = new WebGL(mem, canvas, (s) => logs.push(s));
  const u = new Uint32Array(mem.buffer);
  const run = (cmds) => { u.set(cmds, 16); webgl.run(64, cmds.length); };
  run([100, 12, 1, 13, 0x8892, 1]); // CoreProfile; CreateBuffer(1); BindBuffer(ARRAY_BUFFER, 1)
  assert.deepEqual(calls.at(-1), ["bindBuffer", 0x8892, { buffer: 1 }]);
  let prevented = false;
  handlers.webglcontextlost({ preventDefault: () => (prevented = true) });
  assert.ok(prevented, "the context is asked back");
  assert.equal(Atomics.load(w, 0), DEVICE_LOST);
  handlers.webglcontextrestored();
  await flush();
  assert.equal(Atomics.load(w, 0), DEVICE_NOT_RESET);
  assert.ok(!logs.some((l) => /textures are gone/.test(l)), logs.join("\n"));
  run([13, 0x8892, 1]); // a stale handle: none (WebGL takes undefined as null), not the lost context's buffer
  assert.equal(calls.at(-1)[2] ?? null, null);
  run([12, 1, 13, 0x8892, 1]); // the program's rebuilt objects, numbered from the start
  assert.deepEqual(calls.at(-1), ["bindBuffer", 0x8892, { buffer: 2 }]);

  // 3D blocked for the site (after GPU crashes, at the reload): the GL program's context can't be
  // made: the page says so (#gpu-blocked), not a white canvas.
  blocked = true;
  assert.throws(() => new WebGL(mem, { getContext: () => null, addEventListener() {}, style: {} }, () => {}), /no WebGL2/);
  assert.equal(shown.length, 1);
  assert.equal(shown[0].id, "gpu-blocked");
  assert.match(shown[0].textContent, /turned off 3D graphics/);
}
// A device that can't hold (deusex-web issue 2212: headless Chrome lost each new WebGPU device within five
// frames, 285 times in one run): more than MAX_LOSSES losses within LOSS_WINDOW_MS reload on the
// fallback instead of making yet another device. Losses spread wider than the window don't, and
// neither does a loss with no fallback to reload to (a WebGL context: the reload would come back on
// WebGL and only throw the session away), which keeps recovering in place.
{
  const lossLoop = async (gapMs, what = "WebGPU device", fallback = { d3d9: "gl" }) => {
    const e = env(), g = new GpuLoss(e), w = word();
    g.attach(w);
    let made = 0;
    for (let i = 0; i <= GpuLoss.MAX_LOSSES && !e.reloaded.length; i++) {
      // The new device is there at once; lost again (the program saw NOT_RESET, then LOST).
      const done = g.lost(what, async () => (made++, true), fallback);
      await flush();
      await e.advance(gapMs);
      Atomics.store(w, 0, DEVICE_LOST);
      await e.advance(200);
      await done;
    }
    return { e, made };
  };
  const fast = await lossLoop(150);
  assert.equal(fast.made, GpuLoss.MAX_LOSSES, "no new device after MAX_LOSSES losses in the window");
  assert.equal(fast.e.reloaded.length, 1);
  assert.deepEqual(fast.e.reloaded[0].params, { d3d9: "gl" });
  assert.ok(fast.e.logs.some((l) => /: reloading \(d3d9=gl\)/.test(l)), fast.e.logs.join("\n"));
  const slow = await lossLoop(GpuLoss.LOSS_WINDOW_MS / GpuLoss.MAX_LOSSES + 1000);
  assert.equal(slow.e.reloaded.length, 0, "losses spread past the window each recover in place");
  assert.equal(slow.made, GpuLoss.MAX_LOSSES + 1);
  const webgl = await lossLoop(150, "WebGL context", null);
  assert.equal(webgl.e.reloaded.length, 0, "a loss with no fallback never reloads on the loss cap\n" + webgl.e.logs.join("\n"));
  assert.equal(webgl.made, GpuLoss.MAX_LOSSES + 1, "each WebGL context loss recovers in place");
}

// 9. The page's running time (runningtime.ts, its own test runningtime_test.mjs; deusex-web issue
// 2619): a wait that decides for good counts only the time the page ran, so a page frozen (its
// browser process suspended) or hidden while it waits doesn't use it up, and the answer it gets when
// it wakes decides.
const { STEP_MS } = await import(join(dir, "runningtime.js"));
// The page frozen for `ms`: its clock jumps, and each due timer fires once when it wakes (a browser
// doesn't catch up an interval's missed ticks).
const freezeFor = (e, ms) => {
  e.t += ms;
  for (const tm of e.timers.values()) tm.due = Math.max(tm.due, e.t);
};
{
  // verifyWebGpu: the read-back within 5000 ms of the page's running time.
  const OK = [51, 102, 153, 255];
  const dev = (map) => ({
    lost: new Promise(() => {}),
    createTexture: () => ({ createView: () => ({}), destroy() {} }),
    createBuffer: () => ({ mapAsync: map, getMappedRange: () => new Uint8Array(OK).buffer, unmap() {}, destroy() {} }),
    createCommandEncoder: () => ({ beginRenderPass: () => ({ end() {} }), copyTextureToBuffer() {}, finish: () => ({}) }),
    queue: { submit() {} },
  });
  // A check whose read-back answers when the test says (`answer`); `verdict` once it decides.
  const check = (e) => {
    const c = { verdict: undefined };
    c.done = verifyWebGpu(dev(() => new Promise((r) => (c.answer = r))), 5000, e).then((v) => (c.verdict = v));
    return c;
  };
  {
    // Issue 2619 (crysweb18 a2): the page asked for the read-back, then froze for 357 s; the answer
    // came as it woke. WebGPU draws.
    const e = env(), c = check(e);
    await e.advance(500);
    freezeFor(e, 357_000);
    await e.advance(500);
    assert.equal(c.verdict, undefined, "a freeze isn't running time");
    c.answer();
    await c.done;
    assert.equal(c.verdict.ok, true, c.verdict.why);
    assert.equal(e.timers.size, 0, "the wait's check stops with the answer");
  }
  {
    // A late answer still decides: 4500 ms of running time, a freeze, then the read-back.
    const e = env(), c = check(e);
    await e.advance(4500);
    freezeFor(e, 60_000);
    await e.advance(0);
    assert.equal(c.verdict, undefined);
    c.answer();
    await c.done;
    assert.equal(c.verdict.ok, true, c.verdict.why);
  }
  {
    // Hidden from the start: no time counts until the page shows; then 5000 ms of it, and no more
    // (the step across the show counts nothing: runningtime.ts counts a step run at both checks).
    const e = env({ running: false }), c = check(e);
    await e.advance(60_000);
    assert.equal(c.verdict, undefined, "hidden time doesn't count");
    e.setRunning(true);
    await e.advance(5000);
    assert.equal(c.verdict, undefined, "4750 ms counted: the step across the show isn't");
    await e.advance(STEP_MS);
    assert.equal(c.verdict?.ok, false, "no read-back in 5000 ms of running time");
    assert.match(c.verdict.why, /no read-back in 5000 ms of the page's running time \(65250 ms in all\)/);
    assert.equal(e.timers.size, 0);
  }
  {
    // A freeze in the budget's last STEP_MS, the read-back answered as the page wakes, after the due
    // check (deusex-web issue 2667, the review's probe: a freeze at 4750 ms gave "no read-back"). The
    // wake's check doesn't decide (runningtime.ts: the jump counts at the next check); the answer does.
    const e = env(), c = check(e);
    await e.advance(4750);
    freezeFor(e, 60_000);
    await e.advance(0);
    assert.equal(c.verdict, undefined, "the wake's check doesn't decide");
    c.answer();
    await c.done;
    assert.equal(c.verdict.ok, true, c.verdict.why);
  }
  {
    // With no answer, the next check decides.
    const e = env(), c = check(e);
    await e.advance(4750);
    freezeFor(e, 60_000);
    await e.advance(0);
    assert.equal(c.verdict, undefined);
    await e.advance(STEP_MS);
    assert.equal(c.verdict?.ok, false, "no read-back");
  }
  {
    // Its wait counts the page's hides (issue 2667, R10): a hide no check saw (Safari runs no timers
    // in a hidden tab) and the step across it counts nothing: it decides a step late.
    const e = env(), c = check(e);
    await e.advance(4750);
    e.hideCount++;
    await e.advance(STEP_MS);
    assert.equal(c.verdict, undefined, "the step across the hide counts nothing");
    await e.advance(STEP_MS);
    assert.equal(c.verdict?.ok, false, "5000 ms of running time");
    assert.match(c.verdict.why, /\(5250 ms in all\)/);
  }
}
{
  // The wait for the program's Reset counts running time as runningtime.ts does (issue 2667, R9):
  // the step across a hide no check saw, and the step across a show, count nothing.
  const e = env(), g = new GpuLoss(e), w = word();
  g.attach(w);
  const done = g.lost("WebGPU device", async () => true);
  await flush();
  Atomics.add(w, 0, GpuLoss.RESET_POLLS * 2 * POLL); // polling, no Reset
  await e.advance(GpuLoss.RESET_MS - 200);
  e.hideCount++; // hidden and shown again, no check between
  freezeFor(e, 60_000);
  await e.advance(0);
  assert.deepEqual(e.reloaded, [], "the step across an unseen hide counts nothing");
  e.setRunning(false); // hidden, its checks throttled to one a second
  freezeFor(e, 1000);
  await e.advance(0);
  freezeFor(e, 1000);
  await e.advance(0);
  e.setRunning(true);
  freezeFor(e, 1000);
  await e.advance(0);
  assert.deepEqual(e.reloaded, [], "nor the step across the show");
  await e.advance(100);
  assert.deepEqual(e.reloaded, [], "RESET_MS - 100 ms counted");
  await e.advance(100);
  assert.equal(e.reloaded.length, 1, "RESET_MS of running time, polling, no Reset: reloaded");
  await done;
}
{
  // The program's Reset as the page wakes from a freeze in the wait's last check: the wake's check
  // doesn't decide (the jump counts at the next), so the Reset is used in place (issue 2667).
  const e = env(), g = new GpuLoss(e), w = word();
  g.attach(w);
  const done = g.lost("WebGPU device", async () => true);
  await flush();
  Atomics.add(w, 0, GpuLoss.RESET_POLLS * 2 * POLL);
  await e.advance(GpuLoss.RESET_MS - 100);
  freezeFor(e, 60_000);
  await e.advance(0);
  assert.deepEqual(e.reloaded, [], "the wake's check doesn't decide");
  Atomics.store(w, 0, DEVICE_OK); // the program's Reset, as it wakes
  await e.advance(100);
  await done;
  assert.equal(g.outcome, "in-place");
  assert.deepEqual(e.reloaded, []);
}
{
  // GpuLoss: a new device that comes as the page wakes from a freeze is used; the wall clock's
  // RECREATE_MS (passed in the freeze) doesn't reload onto the fallback.
  const e = env(), g = new GpuLoss(e), w = word();
  g.attach(w);
  let answer;
  const done = g.lost("WebGPU device", () => new Promise((r) => (answer = r)), { d3d9: "gl" });
  await e.advance(1000);
  freezeFor(e, 60_000);
  await e.advance(100);
  assert.deepEqual(e.reloaded, [], "a freeze isn't the recreate's running time");
  answer(true);
  await flush();
  assert.equal(Atomics.load(w, 0), DEVICE_NOT_RESET);
  Atomics.store(w, 0, DEVICE_OK);
  await e.advance(200);
  await done;
  assert.equal(g.outcome, "in-place");
  assert.deepEqual(e.reloaded, []);
  assert.equal(e.timers.size, 0, "the recreate's wait stopped with the answer");
  // Hidden while recreating: waited for; once shown, RECREATE_MS of running time, then the fallback.
  const e2 = env({ running: false }), g2 = new GpuLoss(e2);
  g2.attach(word());
  const done2 = g2.lost("WebGPU device", () => new Promise(() => {}), { d3d9: "gl" });
  await e2.advance(GpuLoss.RECREATE_MS * 2);
  assert.deepEqual(e2.reloaded, [], "hidden time isn't the recreate's");
  e2.setRunning(true);
  await e2.advance(GpuLoss.RECREATE_MS);
  assert.deepEqual(e2.reloaded, [], "the step across the show isn't running time (runningtime.ts)");
  await e2.advance(STEP_MS);
  await done2;
  assert.deepEqual(e2.reloaded[0]?.params, { d3d9: "gl" });
}
{
  // The recreate wait and watchRestore count the page's hides too (issue 2676): the step across a
  // hide no check saw counts nothing, so each decides a step late.
  const e = env(), g = new GpuLoss(e);
  g.attach(word());
  const done = g.lost("WebGPU device", () => new Promise(() => {}), { d3d9: "gl" });
  await e.advance(GpuLoss.RECREATE_MS - STEP_MS);
  e.hideCount++; // hidden and shown again, no check between
  await e.advance(STEP_MS);
  assert.deepEqual(e.reloaded, [], "the recreate's step across an unseen hide counts nothing");
  await e.advance(STEP_MS);
  await done;
  assert.deepEqual(e.reloaded[0]?.params, { d3d9: "gl" }, "RECREATE_MS of running time: the fallback");
  const c = { h: {} };
  c.addEventListener = (k, f) => ((c.h[k] ??= []).push(f));
  const ec = env();
  let timedOut = 0;
  watchRestore(c, "WebGL context", 1000, () => timedOut++, ec);
  c.h.webglcontextlost.forEach((f) => f({}));
  await ec.advance(1000 - STEP_MS);
  ec.hideCount++;
  await ec.advance(STEP_MS);
  assert.equal(timedOut, 0, "the restore's step across an unseen hide counts nothing");
  await ec.advance(STEP_MS);
  assert.equal(timedOut, 1, "1000 ms of running time: the last resort");
}

console.log("gpuloss_test: ok");
process.exit(0);
