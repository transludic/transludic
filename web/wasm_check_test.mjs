// build-wasm.sh runs $WASM_CHECK on a release module and fails when it does (deusex-web issue 3037).
// The script itself runs, with stand-ins for cargo, wasm-bindgen and the module's other checks.
// Run: node web/wasm_check_test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const tmp = mkdtempSync(join(tmpdir(), "theseus-wasmcheck-"));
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
  file("Cargo.toml", "[workspace]\nmembers = [\n]\n");
  file("bin/cargo", "#!/bin/sh\n", 0o755);
  file("bin/wasm-bindgen", '#!/bin/sh\nmkdir -p "$2"; echo wasm > "$2/mine_bg.wasm"\n', 0o755);
  for (const s of ["wasm_frames", "wasm_bss", "wasm_split", "wasm_memory"]) file(`web/${s}.py`, "");
  const check = file("check.py", "import sys\nprint('CHECK', *sys.argv[1:])\nsys.exit('bad' in __import__('os').environ.get('MODULE', ''))\n");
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
  // Without one the build says so.
  r = build({}, "--release");
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /^mine: no WASM_CHECK: its loops were not checked$/m);
  // A debug build isn't optimized: nothing to check.
  r = build({ WASM_CHECK: check });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.doesNotMatch(r.stdout, /CHECK/);
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
console.log("wasm_check: ok");
