// The check of a finished module's frames (web/wasm_frames.py, run by build-wasm.sh; issue 3001:
// p2c in tc's IR mode overflowed a Safari worker's stack 50 calls deep, 441 locals a frame). The
// modules here are assembled by hand from the WebAssembly binary format, so what the check reads
// is checked against the format, not against itself.
// Run: node web/wasm_frames_test.mjs   (node 22 and python3; no build, no node_modules)
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const web = import.meta.dirname;
const tmp = mkdtempSync(join(tmpdir(), "theseus-wasmframes-"));

const leb = (n) => {
  const out = [];
  do {
    const b = n & 0x7f;
    n >>>= 7;
    out.push(n ? b | 0x80 : b);
  } while (n);
  return out;
};
const str = (s) => [...leb(Buffer.byteLength(s)), ...Buffer.from(s)];
const section = (id, body) => [id, ...leb(body.length), ...body];
const vec = (items) => [...leb(items.length), ...items.flat()];
const I32 = 0x7f, I64 = 0x7e, F64 = 0x7c, EXTERNREF = 0x6f;

// A module of `funcs`: [name, parameter types, [[count, type]...] local groups]. `noted`: the
// "tcir.frame" section's numbers (none: no section). `imports` function imports come first in
// the index space, as in every module wasm-bindgen writes.
function module(funcs, noted, { imports = 1, names = true } = {}) {
  const types = [[0x60, ...vec([[EXTERNREF]]), ...vec([])], ...funcs.map(([, params]) => [0x60, ...vec(params.map((t) => [t])), ...vec([[I32]])])];
  const imported = Array.from({ length: imports }, (_, i) => [...str("env"), ...str(`imp${i}`), 0, 0]);
  const memory = [...str("env"), ...str("memory"), 2, 3, 1, 2]; // shared, with a maximum
  const bodies = funcs.map(([, , locals]) => {
    const body = [...vec(locals.map(([count, type]) => [...leb(count), type])), 0x41, 0, 0x0b];
    return [...leb(body.length), ...body];
  });
  const nameMap = vec(funcs.map(([name], i) => [...leb(imports + i), ...str(name)]));
  const bytes = [
    0, 0x61, 0x73, 0x6d, 1, 0, 0, 0,
    ...section(1, vec(types)),
    ...section(2, vec([...imported, memory])),
    ...section(3, vec(funcs.map((_, i) => leb(i + 1)))),
    ...section(10, vec(bodies)),
    ...(noted ? section(0, [...str("tcir.frame"), ...noted.flatMap((n) => [n & 255, (n >> 8) & 255, (n >> 16) & 255, n >>> 24])]) : []),
    ...(names ? section(0, [...str("name"), 0, ...leb(str("m").length), ...str("m"), 1, ...leb(nameMap.length), ...nameMap]) : []),
    ...section(0, [...str("producers"), 0]),
  ];
  return Uint8Array.from(bytes);
}

let n = 0;
function check(bytes) {
  const path = join(tmp, `m${n++}.wasm`);
  writeFileSync(path, bytes);
  const r = spawnSync("python3", ["-I", join(web, "wasm_frames.py"), path], { encoding: "utf8" });
  return { rc: r.status, out: r.stdout + r.stderr };
}

const RUST = "p2c_p2c[5b387be5d6efd572]::generated::";
try {
  // Sanity of the hand-built modules: the engine accepts them (a wrong byte would fail here).
  assert.ok(WebAssembly.validate(module([["t_437c00_ret", [I32, I32, I32], [[300, I32], [100, I64], [38, F64]]]], [441])));

  // The crates' number covers the module: 3 parameters + 438 locals = 441, as measured. A
  // larger function that isn't translated code (winapi, std) doesn't count.
  let r = check(module([
    ["t_437c00_ret", [I32, I32, I32], [[300, I32], [100, I64], [38, F64]]],
    ["tcc_401050", [I32], [[3, I32]]],
    ["winapi[c7bb54bc00fdcac9]::user32::wsprintf", [I32], [[900, I32]]],
    [`${RUST}f_437c00`, [I32, I32], [[31, I32]]],
  ], [153, 441, 0]));
  assert.equal(r.rc, 0, r.out);
  assert.match(r.out, /largest translated frame 441 \(t_437c00_ret\); crates measured 441, bound computed from 441/);

  // wasm-opt may grow the largest function a little (a helper merged into its only caller):
  // within an eighth passes, more fails the build.
  r = check(module([["t_437c00_ret", [I32, I32, I32], [[493, I32]]]], [441]));
  assert.equal(r.rc, 0, r.out);
  r = check(module([["t_437c00_ret", [I32, I32, I32], [[494, I32]]]], [441]));
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /largest translated frame 497 \(t_437c00_ret\).*more than an eighth over/);

  // Every kind of IR function counts: groups, calling-convention entries, outlined x87 paths
  // and the variants of one function.
  for (const name of [
    "tg_1598a7b",
    "tr_418820",
    "tr_434800_fast",
    "tm_401000",
    "tcc_401050",
    "x87_slow_4288f0_b0_x871",
    "t_42a340_windows_145",
    "t_434800_fast",
    "t_418820",
  ]) {
    r = check(module([[name, [I32], [[400, I32]]]], [200]));
    assert.equal(r.rc, 1, `${name}: ${r.out}`);
    assert.match(r.out, new RegExp(`largest translated frame 401 \\(${name}\\)`));
  }
  // Runtime entries IR code calls aren't translated functions.
  r = check(module([["tcir_rep_movs", [I32], [[400, I32]]], ["t_401000", [I32], [[10, I32]]]], [11]));
  assert.equal(r.rc, 0, r.out);

  // A function left in Rust mode, or a Rust wrapper, is measured here only: under the least
  // frame a program is taken to have (128, plus the eighth) it passes, above it fails.
  r = check(module([["t_401000_ret", [I32], [[40, I32]]], [`${RUST}x402000`, [I32], [[107, I32]]]], [41]));
  assert.equal(r.rc, 0, r.out);
  assert.match(r.out, /largest translated frame 108 .*generated::x402000\); crates measured 41, bound computed from 128/);
  r = check(module([["t_401000_ret", [I32], [[40, I32]]], [`${RUST}x402000`, [I32], [[144, I32]]]], [41]));
  assert.equal(r.rc, 1, r.out);

  // IR functions whose crates measured nothing: the page would use a bound made for no frame.
  r = check(module([["t_401000_ret", [I32], [[40, I32]]]], null));
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /1 IR functions \(e\.g\. t_401000_ret\) but no crate measured a frame/);
  r = check(module([["t_401000_ret", [I32], [[40, I32]]]], [0, 0]));
  assert.equal(r.rc, 1, r.out);

  // A Rust-mode module (no IR function, nothing measured) passes unread, whatever its frames.
  r = check(module([[`${RUST}x402000`, [I32], [[900, I32]]]], null));
  assert.deepEqual(r, { rc: 0, out: "" });
  r = check(module([[`${RUST}x402000`, [I32], [[900, I32]]]], [0]));
  assert.deepEqual(r, { rc: 0, out: "" });

  // Function indices count the imports first: with none, or several, the names still meet
  // their bodies.
  for (const imports of [0, 1, 7]) {
    r = check(module([["memcpy", [I32], [[999, I32]]], ["t_401000_ret", [I32, I32], [[150, I32]]]], [152], { imports }));
    assert.equal(r.rc, 0, `${imports} imports: ${r.out}`);
    assert.match(r.out, /largest translated frame 152 \(t_401000_ret\)/);
  }

  // Measured frames but no names to find the translated functions by: refused, not passed.
  r = check(module([["t_401000_ret", [I32], [[40, I32]]]], [41], { names: false }));
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /no translated function has a name/);

  // Not a module at all: only refused when it says crates measured frames.
  writeFileSync(join(tmp, "junk.wasm"), "junk");
  assert.equal(spawnSync("python3", ["-I", join(web, "wasm_frames.py"), join(tmp, "junk.wasm")]).status, 0);

  // build-wasm.sh runs the check on the module it has finished, before the DLLs' code is split
  // out of it.
  const build = readFileSync(join(web, "..", "build-wasm.sh"), "utf8");
  const at = build.indexOf("python3 -I web/wasm_frames.py $out_dir/${file}/${file}_bg.wasm");
  assert.ok(at > build.indexOf('"$wasm_opt" -Oz -g $skip'), "the check runs after wasm-opt");
  assert.ok(at < build.indexOf("python3 -I web/wasm_split.py"), "the check runs before the split");

  console.log("wasm_frames_test: ok");
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
