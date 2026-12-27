// build-wasm.sh runs $WASM_CHECK on a release module and fails when it does (deusex-web issue 3037).
// The script itself runs, with stand-ins for cargo, wasm-bindgen and the module's other checks.
// Run: node web/loops_check_test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const tmp = mkdtempSync(join(tmpdir(), "theseus-loopscheck-"));
const file = (name, text, mode = 0o644) => {
  const p = join(tmp, name);
  mkdirSync(join(p, ".."), { recursive: true });
  writeFileSync(p, text);
  chmodSync(p, mode);
  return p;
};
try {
  copyFileSync(join(import.meta.dirname, "..", "build-wasm.sh"), join(tmp, "build-wasm.sh"));
  file("extern-builtins-check.sh", "");
  file("Cargo.toml", '[workspace]\nmembers = [\n    "mine",\n]\n');
  file("bin/cargo", "#!/bin/sh\n", 0o755);
  file("bin/wasm-bindgen", '#!/bin/sh\nmkdir -p "$2"; echo wasm > "$2/mine_bg.wasm"\n', 0o755);
  for (const s of ["wasm_frames", "wasm_bss", "wasm_split", "wasm_memory", "wasm_requests", "build_mode"]) file(`web/${s}.py`, "");
  const check = file("check.py", "import os, sys\nprint('CHECK', *sys.argv[1:])\nmode = os.environ.get('MODULE', '')\n"
    + "if mode == 'unread':\n    open(sys.argv[2].removesuffix('.wasm') + '.loops.txt', 'w').write('NOT READ: 2 in mine\\n1\\n2\\n')\n"
    + "sys.exit(mode == 'bad')\n");
  const build = (env, ...mode) =>
    spawnSync("bash", ["build-wasm.sh", ...mode, "mine"], {
      cwd: tmp,
      encoding: "utf8",
      env: { PATH: `${join(tmp, "bin")}:${process.env.PATH}`, HOME: tmp, WASM_OPT: "/nonexistent", ...env },
    });
  let r = build({ WASM_CHECK: check }, "--release");
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /^CHECK --wasm web\/exe\/mine\/mine_bg\.wasm$/m);
  assert.match(r.stdout, /wasm memory minimum/);
  // The check fails: so does the build, before anything else is done with the module.
  r = build({ WASM_CHECK: check, MODULE: "bad" }, "--release");
  assert.notEqual(r.status, 0);
  assert.doesNotMatch(r.stdout, /wasm memory minimum/);
  // Loops nobody has read: the build passes, and its last line says so.
  const report = join(tmp, "web/exe/mine/mine_bg.loops.txt");
  r = build({ WASM_CHECK: check, MODULE: "unread" }, "--release");
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(r.stdout.trimEnd().split("\n").at(-1), "NOT READ: 2 in mine (web/exe/mine/mine_bg.loops.txt)");
  assert(existsSync(report));
  // Without a check the build says so, and an earlier build's report is gone.
  r = build({}, "--release");
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /^mine: no WASM_CHECK: its loops were not checked$/m);
  assert(!existsSync(report));
  assert.doesNotMatch(r.stdout, /NOT READ/);
  // A debug build isn't optimized: nothing to check.
  r = build({ WASM_CHECK: check });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.doesNotMatch(r.stdout, /CHECK/);
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
console.log("loops_check: ok");
