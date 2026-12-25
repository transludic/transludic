// web/wasm_check.py finds what wasm-ld links with only a warning (a call whose signature differs from
// the function's definition, a target feature outside the page's set), and build-wasm.sh runs it on
// a tc IR-mode build's linked module and on no other build (deusex-web issue 2957).
// Modules here are written by hand, and build-wasm.sh runs in a scratch tree against commands that
// only record their arguments: no build, no toolchain.
// Run: node web/wasm_check_test.mjs   (node 22, bash and python3; no node_modules)
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const web = import.meta.dirname;
const root = join(web, "..");
const tmp = mkdtempSync(join(tmpdir(), "theseus-wasmcheck-"));

// --- modules ---
function leb(n) {
  const out = [];
  do {
    const b = n & 0x7f;
    n >>>= 7;
    out.push(n ? b | 0x80 : b);
  } while (n);
  return out;
}
const str = (s) => [...leb(Buffer.byteLength(s)), ...Buffer.from(s)];
const custom = (name, body) => [0, ...leb(str(name).length + body.length), ...str(name), ...body];
/** The name section: the module's name (subsection 0), the functions' (1), the locals' (2, empty). */
function names(functions) {
  const sub = (id, body) => [id, ...leb(body.length), ...body];
  const list = [...leb(functions.length), ...functions.flatMap((f, k) => [...leb(k), ...str(f)])];
  return custom("name", [...sub(0, str("m")), ...sub(1, list), ...sub(2, leb(0))]);
}
/** target_features: "+name" by default, or a name with its own prefix ("-x", "=x"). */
function features(list) {
  return custom("target_features", [
    ...leb(list.length),
    ...list.flatMap((f) => (/^[-=]/.test(f) ? [f.charCodeAt(0), ...str(f.slice(1))] : [0x2b, ...str(f)])),
  ]);
}
// A type section with no types, so the custom sections aren't the whole module.
const module = (...sections) => Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 1, 1, 0, ...sections.flat()]);
function write(name, bytes) {
  const path = join(tmp, name);
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, bytes);
  return path;
}
function check(...args) {
  const r = spawnSync("python3", ["-I", join(web, "wasm_check.py"), ...args], { encoding: "utf8" });
  return { rc: r.status, out: r.stdout + r.stderr };
}

const PAGE = ["atomics", "bulk-memory", "mutable-globals", "nontrapping-fptoint", "sign-ext", "simd128"];
const fns = ["main", "runtime::tcir::shim", "t_401000", "x87_return_st0"];

try {
  // What a build links today: nothing found.
  const clean = write("clean.wasm", module(names(fns), features(PAGE)));
  let r = check(clean);
  assert.equal(r.rc, 0, r.out);
  assert.match(r.out, /4 named functions, 0 mismatched signatures, features atomics bulk-memory .*: ok/);

  // wasm-ld's stub for a call whose signature isn't the definition's: found and named, however many
  // functions surround it (the names are scanned as bytes first, then read one by one).
  const many = Array.from({ length: 3000 }, (_, k) => `f${k}`);
  const stubs = write(
    "stubs.wasm",
    module(names([...many, "signature_mismatch:tcir_call", ...fns, "signature_mismatch:fma"]), features(PAGE)),
  );
  r = check(stubs);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /3006 named functions, 2 mismatched signatures/);
  assert.match(r.out, /FAILED: 2 functions are called with a signature they aren't defined with \(each call traps\): fma, tcir_call/);
  // The text alone, in a name that isn't a stub's, is no finding.
  r = check(write("text.wasm", module(names(["about_signature_mismatch:x", ...fns]), features(PAGE))));
  assert.equal(r.rc, 0, r.out);
  // A module with the names stripped can't be checked: that fails, it doesn't pass.
  r = check(write("stripped.wasm", module(features(PAGE))));
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /no function names/);

  // tail-call is enabled by tc's Config::wasm_bodies and supported by Chrome 112+, Firefox 121+,
  // and Safari 18.2+, so it is in ALLOWED.
  r = check(write("tail.wasm", module(names(fns), features([...PAGE, "tail-call"]))));
  assert.equal(r.rc, 0, r.out);
  assert.match(r.out, /features atomics bulk-memory .* tail-call: ok/);
  // A feature the page's browsers don't all have, which only llc's objects brought in.
  const relaxed = write("relaxed.wasm", module(names(fns), features([...PAGE, "relaxed-simd", "exception-handling"])));
  r = check(relaxed);
  assert.equal(r.rc, 1, r.out);
  // The finding says where the list is, for the day a browser feature joins it.
  assert.match(
    r.out,
    /features outside the allowed list \(to allow one, add it to ALLOWED in web\/wasm_check\.py, [^)]*\): exception-handling relaxed-simd$/m,
  );
  // A feature marked other than "used" is named with its mark, and is a finding.
  r = check(write("required.wasm", module(names(fns), features([...PAGE, "=shared-mem"]))));
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /: =shared-mem$/m);
  // No target_features section: nothing says what the module needs.
  r = check(write("nofeatures.wasm", module(names(fns))));
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /no target_features section/);

  // --features-of: the same program built in Rust mode has the same features, in any order.
  const rust = write("rust.wasm", module(features([...PAGE].reverse()), names(["main"])));
  r = check(clean, "--features-of", rust);
  assert.equal(r.rc, 0, r.out);
  const fewer = write("fewer.wasm", module(names(fns), features(PAGE.slice(1))));
  r = check(clean, "--features-of", fewer);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /features differ from .*fewer\.wasm's: more \['atomics'\], fewer \[\]/);
  r = check(fewer, "--features-of", clean);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /more \[\], fewer \['atomics'\]/);

  // Not a module it can read: status 2, never 0.
  for (const [name, bytes] of [
    ["text.txt", Buffer.from("not wasm")],
    ["cut.wasm", module(names(fns), features(PAGE)).subarray(0, 30)],
    ["empty.wasm", Buffer.alloc(0)],
  ]) {
    r = check(write(name, bytes));
    assert.equal(r.rc, 2, `${name}: ${r.out}`);
  }
  assert.equal(check(join(tmp, "missing.wasm")).rc, 2);
  assert.equal(check().rc, 2);
  assert.equal(check(clean, "--features-of").rc, 2);
  assert.equal(check(clean, "--features-of", join(tmp, "missing.wasm")).rc, 2);

  // --- build-wasm.sh ---
  // A scratch checkout: the real build-wasm.sh and wasm_check.py, programs that are only a
  // Cargo.toml (an IR-mode one has ir/lowered.txt, which tc writes in IR mode and removes in Rust
  // mode), and cargo, wasm-bindgen and python3 that record their arguments. cargo's "link" copies
  // $LINKED to where the build expects the module; python3 runs wasm_check.py for real.
  const tree = join(tmp, "tree");
  const bin = join(tmp, "bin");
  const log = join(tmp, "commands.log");
  for (const d of [bin, join(tree, "web")]) mkdirSync(d, { recursive: true });
  copyFileSync(join(root, "build-wasm.sh"), join(tree, "build-wasm.sh"));
  copyFileSync(join(web, "wasm_check.py"), join(tree, "web", "wasm_check.py"));
  writeFileSync(join(tree, "extern-builtins-check.sh"), "exit 0\n");
  const python = spawnSync("bash", ["-c", "command -v python3"], { encoding: "utf8" }).stdout.trim();
  assert.ok(python, "python3");
  const tool = (name, body) => {
    writeFileSync(join(bin, name), `#!/bin/bash\necho "${name} $*" >> "$COMMANDS"\n${body}\n`);
    chmodSync(join(bin, name), 0o755);
  };
  tool(
    "cargo",
    `for a in "$@"; do if [[ $prev == -p ]]; then p=$a; fi; prev=$a; done
dir=$CARGO_TARGET_DIR/wasm32-unknown-unknown/debug
mkdir -p "$dir" && cp "$LINKED" "$dir/\${p//-/_}.wasm"`,
  );
  tool("wasm-bindgen", "");
  tool("python3", `case "$2" in web/wasm_check.py) exec ${python} "$@" ;; web/wasm_memory.py) echo 0 0 ;; web/wasm_requests.py) exit "\${REQUESTS:-0}" ;; esac`);
  const crate = (dir, name, ir) => {
    mkdirSync(join(tree, dir, ir ? "ir" : "."), { recursive: true });
    writeFileSync(join(tree, dir, "Cargo.toml"), `[package]\nname = "${name}"\n`);
    if (ir) writeFileSync(join(tree, dir, "ir", "lowered.txt"), "# entry blocks instrs (tc IR mode)\n401000 3 17\n");
  };
  // In the root workspace: a Rust-mode program, an IR-mode one, a Rust-mode one whose name the
  // IR-mode one's starts with, and a Rust-mode program of several crates beside an IR-mode crate
  // of another program.
  writeFileSync(
    join(tree, "Cargo.toml"),
    `[workspace]\nmembers = [\n    "out/plain",\n    "out/lowered",\n    "out/plaint",\n    "out/two/prog",\n    "out/two/dll",\n    "out/twox/dll",\n]\n`,
  );
  crate("out/plain", "plain", false);
  crate("out/lowered", "plaint", true);
  crate("out/plaint", "plain_t", false);
  crate("out/two/prog", "two_prog", false);
  crate("out/two/dll", "two_dll", false);
  crate("out/twox/dll", "twox_dll", true);
  // A program with a workspace of its own (a game's layout): the program's crate, and its DLLs'
  // crates beside it, one of them in IR mode; and the same layout all in Rust mode.
  for (const [dir, prefix, ir] of [["out/game", "gam", true], ["out/quiet", "qui", false]]) {
    mkdirSync(join(tree, dir), { recursive: true });
    writeFileSync(join(tree, dir, "Cargo.toml"), `[workspace]\nmembers = ["prog", "main", "dll"]\n`);
    crate(`${dir}/prog`, `${prefix}_prog`, false);
    crate(`${dir}/main`, `${prefix}_main`, false);
    crate(`${dir}/dll`, `${prefix}_dll`, ir);
  }

  function build(program, linked, more = {}) {
    rmSync(log, { force: true });
    const env = { ...process.env, ...more, PATH: `${bin}:${process.env.PATH}`, COMMANDS: log, LINKED: linked };
    for (const k of ["CARGO_TARGET_DIR", "WASM_OUT", "WASM_OUT_DIR", "WASM_WORKSPACE", "WASM_SPLIT", "WASM_FEATURES", "WASM_PAGE"]) {
      delete env[k];
    }
    const r = spawnSync("bash", ["build-wasm.sh", program], { cwd: tree, env, encoding: "utf8" });
    const commands = existsSync(log) ? readFileSync(log, "utf8").trim().split("\n") : [];
    return { rc: r.status, out: r.stdout + r.stderr, commands };
  }
  const checked = (b) => b.commands.filter((c) => c.includes("wasm_check"));
  const at = (b, start) => b.commands.findIndex((c) => c.startsWith(start));

  // Rust-mode builds: no check and nothing printed about one, even of a module the check would
  // fail.
  for (const program of ["plain", "two_prog", "qui_prog"]) {
    const b = build(program, stubs);
    assert.equal(b.rc, 0, `${program}: ${b.out}`);
    assert.deepEqual(checked(b), [], program);
    assert.doesNotMatch(b.out, /wasm_check/, program);
    assert.ok(at(b, "cargo ") >= 0 && at(b, "wasm-bindgen ") > at(b, "cargo "), `${program}: ${b.commands}`);
  }
  // IR-mode builds: the check runs on the module cargo linked, after cargo and before wasm-bindgen.
  for (const program of ["plaint", "gam_prog"]) {
    const b = build(program, clean);
    assert.equal(b.rc, 0, `${program}: ${b.out}`);
    assert.deepEqual(checked(b), [`python3 -I web/wasm_check.py target/wasm32-unknown-unknown/debug/${program}.wasm`]);
    assert.ok(at(b, "cargo ") >= 0 && at(b, "cargo ") < at(b, "python3 -I web/wasm_check.py"), `${program}: ${b.commands}`);
    assert.ok(at(b, "python3 -I web/wasm_check.py") < at(b, "wasm-bindgen "), `${program}: ${b.commands}`);
    assert.match(b.out, /wasm_check: .*: 4 named functions, 0 mismatched signatures, .*: ok/);
    // A finding fails the build there: nothing is written for the page.
    for (const [bad, what] of [[stubs, /2 functions are called with a signature/], [relaxed, /add it to ALLOWED in web\/wasm_check\.py.*: exception-handling relaxed-simd$/m]]) {
      const f = build(program, bad);
      assert.notEqual(f.rc, 0, `${program}: ${f.out}`);
      assert.match(f.out, what);
      assert.equal(checked(f).length, 1);
      assert.deepEqual(f.commands.filter((c) => c.startsWith("wasm-bindgen")), [], `${program}: ${f.out}`);
    }
  }
  // web/wasm_requests.py (wasm_requests_test.mjs) runs on what the page gets, in both modes, and
  // its finding fails the build.
  for (const program of ["plain", "plaint", "gam_prog"]) {
    const requests = `python3 -I web/wasm_requests.py web/exe/${program}/${program}_bg.wasm`;
    const b = build(program, clean);
    assert.equal(b.rc, 0, `${program}: ${b.out}`);
    assert.deepEqual(b.commands.filter((c) => c.includes("wasm_requests")), [requests]);
    assert.ok(at(b, "wasm-bindgen ") < at(b, requests), `${program}: ${b.commands}`);
    const f = build(program, clean, { REQUESTS: "1" });
    assert.notEqual(f.rc, 0, `${program}: ${f.out}`);
    assert.equal(f.commands.at(-1), requests, program);
  }
  console.log("wasm_check_test: ok");
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
