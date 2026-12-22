// Every program the page can start gets a memory its module fits in (web/wasm_memory.py): the guest
// size build-wasm.sh builds it with against PROGRAMS' `memory` in host.ts. A missing guest_feature
// case (the default 1 GB guest under a smaller page memory) is a LinkError at start: Prey's, then
// both Thief demos' and the Deus Ex demo's. Also the check itself: what it reads from host.ts is
// what the page evaluates, and it fails on each way a module can't be instantiated.
// Run: node web/wasm_memory_test.mjs   (node 22 and python3; no build, no node_modules)
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

if (!process.features.typescript) {
  const flags = ["--experimental-transform-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}

const web = import.meta.dirname;
const root = join(web, "..");
const page = join(web, "host.ts");
const build = join(root, "build-wasm.sh");
const tmp = mkdtempSync(join(tmpdir(), "theseus-wasmmem-"));

function check(...args) {
  const r = spawnSync("python3", ["-I", join(web, "wasm_memory.py"), ...args], { encoding: "utf8" });
  return { rc: r.status, out: r.stdout + r.stderr };
}
function write(name, text) {
  const path = join(tmp, name);
  writeFileSync(path, text);
  return path;
}

try {
  // This checkout's page and build.
  const now = check("--page", page, "--build", build);
  assert.equal(now.rc, 0, now.out);

  // What the script reads from host.ts is what the page evaluates: PROGRAMS itself, run with every
  // SHIP_ flag on, as the dev page (HOSTED false) and as a hosted one.
  const source = readFileSync(page, "utf8");
  const block = source.match(/^const PROGRAMS\b[\s\S]*?^\]\);$/m)[0];
  const fallback = source.match(/^const DEFAULT_MEMORY\b.*$/m)[0];
  // The names the block takes from the rest of the page (flags, URLs, helpers).
  const names = [...new Set(block.replace(/\/\/.*$/gm, "").match(/\b[A-Z][A-Z0-9_]{2,}\b/g))].filter((n) => n !== "PROGRAMS");
  const programs = {};
  for (const hosted of [false, true]) {
    const consts = names.filter((n) => new RegExp(`import[^;]*\\b${n}\\b[^;]*from|^(export )?const ${n}\\b`, "m").test(source));
    const module = [
      "type Program = any;",
      ...consts.map((n) => `const ${n}: any = ${n === "HOSTED" ? hosted : n.startsWith("SHIP_") ? true : JSON.stringify("x")};`),
      "const tree = (..._: any[]) => ({});",
      fallback,
      block,
      "export const memory = Object.fromEntries([...PROGRAMS].map(([k, p]) => [k, p.memory ?? DEFAULT_MEMORY]));",
    ].join("\n");
    const { memory } = await import(pathToFileURL(write(`programs-${hosted}.ts`, module)).href);
    Object.assign(programs, memory);
  }
  const listed = check("--page", page, "--list");
  assert.equal(listed.rc, 0, listed.out);
  assert.deepEqual(JSON.parse(listed.out), programs);
  assert.ok(Object.keys(programs).length > 20, "few programs");
  assert.deepEqual(programs.duk_prog, [96, 256]);

  // A build script without a program's case fails that program, and only it.
  const other = join(tmp, "other");
  mkdirSync(join(other, "runtime/src"), { recursive: true });
  cpSync(join(root, "runtime/src/memory.rs"), join(other, "runtime/src/memory.rs"));
  const script = readFileSync(build, "utf8");
  const without = (...progs) => {
    const text = script.split("\n").filter((l) => !progs.some((p) => l.includes(` ${p}) echo "-F runtime/guest`))).join("\n");
    assert.notEqual(text, script);
    writeFileSync(join(other, "build-wasm.sh"), text);
    return join(other, "build-wasm.sh");
  };
  const failed = (r) => [...r.out.matchAll(/^memory check: (\w+): FAILED/gm)].map((m) => m[1]).sort();
  const noDuke = check("--page", page, "--build", without("duk_prog"));
  assert.equal(noDuke.rc, 1, noDuke.out);
  assert.deepEqual(failed(noDuke), ["duk_prog"]);

  // The page and the build script from different checkouts: a hosted page's entries, in the shapes
  // PROGRAMS uses, with main's build script before and after its cases for them.
  const hostedPage = write("host.ts", `
const PROGRAMS = new Map<string, Program>([
  // ["ghost_prog", { memory: [1, 2] }],
  ...(SHIP_THIEF ? [["thf_prog", {
    title: "Thief Gold [demo]", // memory: [1, 2]
    files: tree("thief"), memory: [288, 1024],
    env: [["THESEUS_IDLE", "0"], ["THESEUS_CWD", "THIEF"]],
  }] as [string, Program]] : []),
  ...(SHIP_THIEF2 ? [["th2_prog", { memory: [288, 1024] }] as [string, Program]] : []),
  ...([
    ...(SHIP_SW ? [["sw_prog", "swdemo", "Shadow Warrior", []]] : []),
    ["gk1_prog", "gk1demo", "Gabriel Knight", [["THESEUS_CWD", "GK"]]],
  ].map(([prog, dir, title, env]) => [prog, { title, files: tree(dir), memory: [96, 256], env }] as [string, Program])),
  ...["mine", "bench"].map((n): [string, Program] => [n, {}]),
]);
const DEFAULT_MEMORY: [number, number] = [1088, 4096];
`);
  assert.deepEqual(JSON.parse(check("--page", hostedPage, "--list").out), {
    thf_prog: [288, 1024], th2_prog: [288, 1024], sw_prog: [96, 256], gk1_prog: [96, 256], mine: [1088, 4096], bench: [1088, 4096],
  });
  assert.deepEqual(failed(check("--page", hostedPage, "--build", without("thf_prog", "th2_prog"))), ["th2_prog", "thf_prog"]);
  assert.equal(check("--page", hostedPage, "--build", build).rc, 0);

  // A program the page doesn't list: a failure, or said to be unchecked.
  const unlisted = ["--page", hostedPage, "--build", build, "--program", "duk_prog"];
  assert.equal(check(...unlisted).rc, 1);
  const allowed = check(...unlisted, "--allow-unlisted");
  assert.equal(allowed.rc, 0);
  assert.match(allowed.out, /duk_prog: NOT CHECKED/);

  // A page whose memory can't be read is an error (2), never a pass.
  for (const [what, text] of [
    ["not a literal", readFileSync(hostedPage, "utf8").replaceAll("[288, 1024]", "THIEF_MEMORY")],
    ["not a plain key", readFileSync(hostedPage, "utf8").replace("memory: [288, 1024] }", "...(X ? { memory: [288, 1024] } : {}) }")],
    ["no PROGRAMS", "const DEFAULT_MEMORY: [number, number] = [1088, 4096];\n"],
    ["empty", "const PROGRAMS = new Map<string, Program>([\n]);\nconst DEFAULT_MEMORY: [number, number] = [1088, 4096];\n"],
  ]) {
    const r = check("--page", write("bad.ts", text), "--build", build);
    assert.equal(r.rc, 2, `${what}: ${r.out}`);
  }

  // Built modules: a hand-made one that imports a function, a table, a global and then its memory.
  const leb = (n) => {
    const out = [];
    do {
      out.push((n & 0x7f) | (n > 0x7f ? 0x80 : 0));
      n = Math.floor(n / 128);
    } while (n);
    return out;
  };
  const str = (s) => [s.length, ...Buffer.from(s)];
  const wasm = (low, high, shared = true, memory = true) => {
    const imports = [
      [...str("m"), ...str("f"), 0, 0],
      [...str("m"), ...str("t"), 1, 0x70, 1, 1, 2],
      [...str("m"), ...str("g"), 3, 0x7f, 0],
      ...(memory ? [[...str("m"), ...str("memory"), 2, shared ? 3 : 1, ...leb(low), ...leb(high)]] : []),
    ];
    const body = [...leb(imports.length), ...imports.flat()];
    return Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 1, 4, 1, 0x60, 0, 0, 2, ...leb(body.length), ...body]);
  };
  const env = (memory) => ({
    m: { f() {}, t: new WebAssembly.Table({ element: "anyfunc", initial: 1, maximum: 2 }), g: new WebAssembly.Global({ value: "i32" }, 0), memory },
  });
  // Small sizes, so that the check's answer is held to the engine's own.
  const smallPage = write("small.ts", readFileSync(hostedPage, "utf8").replaceAll("[288, 1024]", "[2, 4]"));
  for (const [low, high, shared, fits] of [
    [32, 64, true, true],
    [1, 65536, true, true],
    [33, 65536, true, false], // one page more than the page creates
    [32, 63, true, false], // the page's maximum is above the module's
    [32, 64, false, false],
  ]) {
    const bytes = wasm(low, high, shared);
    writeFileSync(join(tmp, "m.wasm"), bytes);
    const r = check("--page", smallPage, "--wasm", `thf_prog=${join(tmp, "m.wasm")}`);
    assert.equal(r.rc, fits ? 0 : 1, `${low} ${high} ${shared}: ${r.out}`);
    const start = () => new WebAssembly.Instance(new WebAssembly.Module(bytes), env(new WebAssembly.Memory({ initial: 32, maximum: 64, shared: true })));
    if (fits) start();
    else assert.throws(start, WebAssembly.LinkError);
  }
  writeFileSync(join(tmp, "m.wasm"), wasm(16534, 65536));
  const live = check("--page", hostedPage, "--wasm", `th2_prog=${join(tmp, "m.wasm")}`);
  assert.equal(live.rc, 1);
  assert.match(live.out, /th2_prog: FAILED, the module declares 16534 pages .* the page creates 4608 /);
  for (const bytes of [wasm(1, 2, true, false), wasm(32, 64).subarray(0, 40), Buffer.from("<html>")]) {
    writeFileSync(join(tmp, "m.wasm"), bytes);
    assert.equal(check("--page", hostedPage, "--wasm", `th2_prog=${join(tmp, "m.wasm")}`).rc, 2);
  }
  console.log(`wasm_memory_test: ok (${Object.keys(programs).length} programs fit)`);
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
