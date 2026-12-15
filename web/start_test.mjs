// Offline check of start.ts's start screen (deusex-web issue 1795): a failure shown after the
// game's first frame stays on the screen (the first-frame timer's done() doesn't wipe it), the
// screen's onDone (the beacon's ready) never fires for it, and onFailed does.
// Run: third_party/node22/bin/node web/start_test.mjs (needs web/node_modules: vite's oxc transform)
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { transformWithOxc } from "vite";

const web = import.meta.dirname;
const dir = mkdtempSync(join(tmpdir(), "start-test-"));
const js = async (src, out) => writeFileSync(join(dir, out), (await transformWithOxc(readFileSync(join(web, src), "utf8"), src, { lang: "ts" })).code);
await js("start.ts", "start.js");
await js("startstatus.ts", "startstatus.js");
await js("frames.ts", "frames.js");
writeFileSync(join(dir, "audio.js"), "export function unlockAudio() {}\n");
const { StartScreen } = await import(join(dir, "start.js"));

globalThis.document = { body: { classList: { remove() {}, toggle() {} } } };
const node = () => ({ isConnected: true, textContent: "", remove() { this.isConnected = false; }, appendChild() {} });

const s = Object.create(StartScreen.prototype);
Object.assign(s, { dom: node(), text: node(), bar: node(), pill: node(), stopped: false, wasm: 0, files: 0, filesAt: 0 });
let done = 0, failed = 0;
s.onDone = () => done++;
s.onFailed = () => failed++;
s.frame(); // the first frame: the screen goes once downloads have been quiet (QUIET_MS)
s.failed("The game stopped: boom");
await new Promise((ok) => setTimeout(ok, 1900)); // past QUIET_MS (1500)
assert.equal(s.dom.isConnected, true, "the failure's screen was removed");
assert.equal(s.text.textContent, "The game stopped: boom");
assert.equal(done, 0, "onDone (the beacon's ready) fired for a crashed start");
assert.equal(failed, 1, "onFailed not called once");
s.done(); // a later done() leaves it too
assert.equal(s.dom.isConnected, true);
assert.equal(done, 0);

// The game's fatal error box (a report of "kind":"fatal", worker.ts) leaves the run going: the
// start screen doesn't cover it, and the beacon doesn't record a crash (onFailed).
const f = Object.create(StartScreen.prototype);
Object.assign(f, { dom: node(), text: node(), bar: node(), pill: node(), stopped: false, wasm: 0, files: 0, filesAt: 0 });
let fFailed = 0;
f.onFailed = () => fFailed++;
f.workerFailed('{"kind":"fatal","message":"Out of video memory"}');
assert.equal(fFailed, 0, "a fatal box counted as a crash");
assert.equal(f.stopped, false, "a fatal box stopped the start screen");
f.workerFailed('{"kind":"trap","message":"unreachable"}');
assert.equal(fFailed, 1);
assert.match(f.text.textContent, /The game stopped: .*unreachable/);
assert.match(readFileSync(join(web, "host.ts"), "utf8"), /onWorkerError = \(json\) => start\.workerFailed\(json\)/);
console.log("start_test: ok");
