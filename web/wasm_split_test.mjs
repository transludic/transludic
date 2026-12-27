// Which functions web/wasm_split.py moves out of a program's module (build-wasm.sh; issues 3013, 3300): in
// tc's IR mode the translated code is in LLVM's functions, whose names don't have the DLL's crate; no code may
// call into a module that may not be loaded; and a pattern that matches nothing fails the build. Small modules
// through Binaryen's own tools (the build's: $WASM_OPT, else wasm-opt on the PATH, and what is beside it).
// Run: node web/wasm_split_test.mjs   (node 22, python3 and Binaryen; no build, no node_modules)
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const web = import.meta.dirname;
const sh = (script, ...args) => {
  const r = spawnSync("bash", ["-c", script, "bash", ...args], { encoding: "utf8" });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  return r.stdout.trim();
};
const found = spawnSync("bash", ["-c", 'command -v "${WASM_OPT:-wasm-opt}"'], { encoding: "utf8" }).stdout.trim();
assert.ok(found, "no wasm-opt (Binaryen): set WASM_OPT, or put it on the PATH, as for build-wasm.sh");
const binaryen = existsSync(join(dirname(found), "wasm-as")) ? dirname(found) : sh('dirname "$(readlink -f "$1")"', found);
const tmp = mkdtempSync(join(tmpdir(), "theseus-wasmsplit-"));

// A build's settings, from build-wasm.sh itself: a program's pattern, and what wasm-opt leaves out before the split.
const script = readFileSync(join(web, "..", "build-wasm.sh"), "utf8");
const patternOf = (prog) => sh(script.match(/^split_pattern\(\) \{\n[^]*?^\}\n/m)[0] + 'split_pattern "$1"', prog);
const skipOf = (pattern, env = "") => sh(`${env}\npattern=$1\n${script.match(/^ *skip=\n.*\n/m)[0]}echo $skip`, pattern);
// What the modules use: only what wasm_split.py lets the tools read.
const FEATURES = readFileSync(join(web, "wasm_split.py"), "utf8").match(/^FEATURES = \[[^\]]*\]/m)[0].match(/--enable-[\w-]+/g).join(" ");

// wasm-split itself, with a copy of what it was asked to move kept as moved.txt.
const tool = join(tmp, "wasm-split");
writeFileSync(tool, `#!/bin/bash
for a in "$@"; do [ "$p" = --manifest ] && cp "$a" '${tmp}/moved.txt'; p=$a; done
exec '${binaryen}/wasm-split' "$@"
`);
chmodSync(tool, 0o755);
const optTool = join(tmp, "wasm-opt"); // (the script takes the one beside wasm-split)
symlinkSync(join(binaryen, "wasm-opt"), optTool);

// A module of functions: a name (a function like no other), or [name, body, exported as]; a name of null is a
// function without one, and a number stands for the function at that index. Beside them (`calls`)
// one of the program's own with a call, which every program has.
const MAIN_LOOP = ["main_loop", '(if (result i32) (local.get 0) (then (call $"main_loop" (i32.load (local.get 0)))) (else (i32.const 7)))', "loop"];
function wasm(functions, table = [], calls = true, imports = 0) {
  const id = (n) => (n === null ? "" : typeof n === "number" ? n : `$"${n.replaceAll('"', "\\22")}"`);
  const text = [...functions, ...(calls ? [MAIN_LOOP] : [])].map((f, i) => {
    const [name, body, out] = Array.isArray(f) ? f : [f];
    return `(func ${id(name)} ${out ? `(export "${out}")` : ""} (param i32) (result i32) ${body ?? `(i32.add (local.get 0) (i32.const ${1000 + i}))`})`;
  });
  const path = join(tmp, "m.wat");
  const imported = Array.from({ length: imports }, (_, i) => `(import "env" "i${i}" (func $env${i} (param i32) (result i32)))`);
  if (imports) imported.push('(import "env" "g" (global i32))', '(import "env" "h" (global (mut i32)))'); // (no functions)
  writeFileSync(path, `(module ${imported.join(" ")} (memory (export "memory") 1)
(table (export "table") ${table.length + 1} funcref) (elem (i32.const 1) ${table.map(id).join(" ")})
${text.join("\n")})`);
  sh(`"$1/wasm-as" -g ${FEATURES} "$2" -o "$3"`, binaryen, path, join(tmp, "dxd_prog_bg.wasm"));
}

const PATTERN = patternOf("dxd_prog");
const COLD = String.raw`(?:${PATTERN})|(?:dxd_\w+\[[0-9a-f]+\]::generated::(cold)_\d+::)`;
function split(functions, { pattern = PATTERN, args = [], table = [], opt = null, calls = true, imports = 0 } = {}) {
  const path = join(tmp, "dxd_prog_bg.wasm");
  wasm(functions, table, calls, imports);
  if (opt !== null) sh(`"$1/wasm-opt" ${FEATURES} -Oz -g $3 -o "$2" "$2"`, binaryen, path, opt);
  rmSync(join(tmp, "moved.txt"), { force: true });
  rmSync(join(tmp, "dxd_prog.split.json"), { force: true });
  const r = spawnSync("python3", ["-I", join(web, "wasm_split.py"), path, pattern, tool, ...args], { encoding: "utf8" });
  const moved = {};
  if (existsSync(join(tmp, "moved.txt"))) {
    for (const block of readFileSync(join(tmp, "moved.txt"), "utf8").trim().split("\n\n")) {
      const [mod, ...fns] = block.split("\n");
      moved[mod] = fns;
    }
  }
  const json = existsSync(join(tmp, "dxd_prog.split.json")) && JSON.parse(readFileSync(join(tmp, "dxd_prog.split.json"), "utf8"));
  return { rc: r.status, out: r.stdout + r.stderr, moved, json };
}

const fn = (crate, addr, part = "part_00") => `dxd_${crate}[9e6e41c402a6d525]::generated::${part}::f_${addr}`;
const core = [fn("core", "10101000"), "t_10101000", "tcc_10101000", fn("zlast", "10500000"), "t_10500000"];
const soft = [fn("softdrv", "10201000"), fn("softdrv", "10202000")];
const ip = [fn("ipdrv", "10301000")];
const others = ["dxd_softdrv[9e6e41c402a6d525]::generated::init", "winapi[c7bb54bc00fdcac9]::user32::wsprintf", "memcpy",
  "tcir_vga_write_1", "tcir_rep_movs", "__wbg_now_10201000ab12cd34", "__wbindgen_10201000"];
try {
  // Rust mode: the matching functions, and nothing else.
  let r = split([...core.slice(0, 1), ...soft, ...ip, ...others]);
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved, { softdrv: soft, ipdrv: ip });
  assert.equal(r.json.calls_checked, true);

  // IR mode: LLVM's functions go with the wrapper at their address: every form of name, and a part of a
  // large function, whose address is inside that function. The other modules' stay, on both sides.
  const ir = ["t_10201000", "tcc_10201000", "t_10201000_ret", "t_10201000_windows_145", "x87_slow_10202000_b0_x871",
    "tg_10201000", "tcir_iat_10201000", "t_10201a40", "x87_return_10201000_b2_x873", "tcipa_10202000", "tgp_10202000",
    "a_new_kind_10201000"];
  r = split([...core, ...soft, ...ip, ...others, ...ir, "t_10301000"]);
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved, { softdrv: [...soft, ...ir], ipdrv: [...ip, "t_10301000"] });
  assert.match(r.out, /3 translated functions split out, with 13 of LLVM's/);

  // tc's functions leave through tail calls: one inside a module moves with it, one into a module that may
  // not be loaded is refused, as a plain call is.
  const leave = (name) => `(return_call $"${name}" (local.get 0))`;
  r = split([core[0], [soft[0], leave("t_10201000")], "t_10201000"]);
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved, { softdrv: [soft[0], "t_10201000"] });
  r = split([[core[0], leave("t_10201000")], soft[0], "t_10201000"]);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /1 calls into code of a module that may not be loaded/);

  // ThinLTO renames an internal function (a large function's second body) when a caller in another module uses it.
  const tm = "tm_10201000.llvm.15019476369871411100", call = (n) => `(call $"${n}" (local.get 0))`;
  r = split([core[0], soft[0], ["tr_10201000", call(tm)], [tm, call("tr_10201a40")], "tr_10201a40"]);
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved, { softdrv: [soft[0], "tr_10201000", tm, "tr_10201a40"] });

  // One with an address in no translated function stays, and is reported.
  r = split([...core, ...soft, "t_401000", "t_7ffe0000", "t_10201000"]);
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved, { softdrv: [...soft, "t_10201000"] });
  assert.match(r.out, /2 functions named by an address outside the translated code stay .*: t_401000, t_7ffe0000/);

  // A small module's functions are directly in `generated`; its init stays.
  const small = "dxd_softdrv[9e6e41c402a6d525]::generated::f_10201000";
  r = split([...core, small, "t_10201000", others[0]]);
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved, { softdrv: [small, "t_10201000"] });

  // Prune to profile: a DLL's cold functions go to the cold module, LLVM's code of them too, whatever the DLL.
  const cold = fn("core", "10102000", "cold_00");
  writeFileSync(join(tmp, "list"), "10102000\n");
  r = split([...core, cold, "t_10102000", ...soft], { pattern: COLD, args: [`cold=${join(tmp, "list")}`] });
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved, { cold: [cold, "t_10102000"], softdrv: soft });

  // Identical functions of the program and of a DLL: each keeps its own, so the program runs without the DLL's
  // module, and the DLL's own calls reach its own once it is there. Merged before the split, the program
  // would call through an empty slot: refused.
  const body = (n) => `(i32.xor (i32.mul (local.get 0) (i32.const ${n})) (i32.shr_u (i32.mul (local.get 0) (i32.const 77)) (i32.const 3)))`;
  const twice = (name, n = 5) => `(i32.add (call $"${name}" (local.get 0)) (call $"${name}" (i32.const ${n})))`;
  const [ours, theirs] = ["x87_slow_10101000_b0_x871", "x87_slow_10201000_b0_x871"];
  const twins = [[theirs, body(3)], [ours, body(3)], [core[0], twice(ours), "ours"], [soft[0], twice(theirs, 6)], ip[0]];
  const table = [core[0], soft[0], ip[0]];
  r = split(twins, { table, opt: skipOf(PATTERN) });
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved.softdrv.sort(), [soft[0], theirs].sort());
  const program = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(join(tmp, "dxd_prog_bg.wasm"))));
  const f = (x, n) => (Math.imul(x, n) ^ (Math.imul(x, 77) >>> 3)) | 0;
  const want = (x, n) => (f(x, 3) + f(n, 3)) | 0;
  assert.equal(program.exports.ours(9), want(9, 5));
  assert.throws(() => program.exports.table.get(2)(9), WebAssembly.RuntimeError); // not loaded yet
  new WebAssembly.Instance(new WebAssembly.Module(readFileSync(join(tmp, "dxd_prog.softdrv.wasm"))), { [r.json.imports]: program.exports });
  assert.equal(program.exports.table.get(2)(9), want(9, 6));

  r = split(twins, { table, opt: "" });
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /calls into code of a module that may not be loaded.*\n.*core.*\(the program\) -> x87_slow_10201000_b0_x871 \(softdrv\)/);
  assert.ok(!r.json);
  // Between two DLLs, and from a DLL into its own: only the first is refused.
  r = split([[theirs, body(3)], [soft[0], twice(theirs)], [ip[0], twice(theirs)], core[0]]);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /ipdrv.*\(ipdrv\) -> x87_slow_10201000_b0_x871 \(softdrv\)/);
  r = split([[theirs, body(3)], [soft[0], twice(theirs)], [soft[1], twice(theirs)], core[0]]);
  assert.equal(r.rc, 0, r.out);

  // A name with quotes in it, which newer versions of Binaryen print as they are.
  const quoted = '<fn as extern "C">::call';
  r = split([core[0], ...soft, [quoted, twice(soft[0])]]);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /<fn as extern "C">::call \(the program\) -> dxd_softdrv/);
  assert.ok(!r.json);
  // A call the script can't read, and a graph without calls: nothing was checked, so the build fails.
  rmSync(optTool);
  writeFileSync(optTool, `#!/bin/bash\necho '  "a" -> "b"; // call'; echo '  "a -> b"; // call'\n`);
  chmodSync(optTool, 0o755);
  r = split([core[0], ...soft]);
  rmSync(optTool);
  symlinkSync(join(binaryen, "wasm-opt"), optTool);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /can't read this call in Binaryen's call graph: "a -> b"; \/\/ call/);
  assert.ok(!r.json);
  r = split([core[0], ...soft], { calls: false });
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /no call in Binaryen's call graph/);
  assert.ok(!r.json);

  // A function without a name goes with its only callers, unless the program's table has it: then it stays
  // where a call through the table finds it before the DLL's module is loaded.
  // The table has it by its index, which counts the imported functions, and Binaryen's name for it doesn't:
  // with two imports, "2" is the function at 4, and the one at 2 is another, in the table (core[0]).
  for (const imports of [0, 2]) {
    const nameless = [core[0], ip[0], [null, body(3)], [soft[0], `(call ${2 + imports} (local.get 0))`]];
    const at = { imports, table: [soft[0], core[0]] };
    r = split(nameless, at);
    assert.equal(r.rc, 0, r.out);
    assert.deepEqual(r.moved, { softdrv: [soft[0], "2"], ipdrv: ip });
    r = split(nameless, { ...at, table: [soft[0], 2 + imports] });
    assert.equal(r.rc, 0, r.out);
    assert.deepEqual(r.moved, { softdrv: [soft[0]], ipdrv: ip });
    const env = { g: 0, h: new WebAssembly.Global({ value: "i32", mutable: true }, 0), i0: (x) => x, i1: (x) => x };
    const alone = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(join(tmp, "dxd_prog_bg.wasm"))), { env });
    assert.equal(alone.exports.table.get(2)(9), f(9, 3));
  }

  // The same through the table alone: the program's code-map entry of a function that no one calls directly.
  const leaves = [[soft[0], body(3)], [core[0], body(3)], [soft[1], body(4)], ...ip];
  r = split(leaves, { table: [soft[0], core[0], soft[1]], opt: "" });
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /1 functions to split out stand for identical ones too/);
  r = split(leaves, { table: [soft[0], core[0], soft[1]], opt: skipOf(PATTERN) });
  assert.equal(r.rc, 0, r.out);

  // Only a build that is split leaves the merging out before the split.
  assert.equal(skipOf(PATTERN), "--skip-pass=duplicate-function-elimination");
  assert.equal(skipOf(PATTERN, "WASM_SPLIT=0"), "");
  assert.equal(skipOf(""), "");

  // Nothing to split out: the build fails, with or without images, and says so.
  writeFileSync(join(tmp, "img"), "x");
  for (const args of [[], [`softdrv=${join(tmp, "img")}`]]) {
    r = split([...core, ...others], { args });
    assert.equal(r.rc, 1, r.out);
    assert.match(r.out, /no function matches/);
    assert.ok(!r.json);
  }
  // So does an image without its functions, but for a pruned build, where they may all be cold.
  r = split([...core, ...soft], { args: [`ipdrv=${join(tmp, "img")}`] });
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /no function of theirs matches .*: ipdrv/);
  r = split([...core, cold, ...soft], { pattern: COLD, args: [`ipdrv=${join(tmp, "img")}`, `cold=${join(tmp, "list")}`] });
  assert.equal(r.rc, 0, r.out);

  console.log("wasm_split_test: ok");
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
