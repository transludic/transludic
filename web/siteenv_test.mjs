// Offline check of siteenv.mjs: the hosted build's settings (vite.host.config.js) take the
// project's new name, UTSUSHI_SITE_*, before the old THESEUS_SITE_* (issue 601).
// Run: node web/siteenv_test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { siteEnv } from "./siteenv.mjs";

assert.equal(siteEnv("SITE_OUT", { THESEUS_SITE_OUT: "/old" }), "/old");
assert.equal(siteEnv("SITE_OUT", { UTSUSHI_SITE_OUT: "/new" }), "/new");
assert.equal(siteEnv("SITE_OUT", { UTSUSHI_SITE_OUT: "/new", THESEUS_SITE_OUT: "/old" }), "/new");
assert.equal(siteEnv("SITE_BASE", { UTSUSHI_SITE_BASE: "", THESEUS_SITE_BASE: "./" }), ""); // set wins, even empty
assert.equal(siteEnv("SITE_BASE", {}), undefined);

// The config reads every SITE_ setting through it, and none by its old name alone.
const config = readFileSync(new URL("./vite.host.config.js", import.meta.url), "utf8");
const code = config.split("\n").filter((l) => !/^\s*(\/\/|\/\*\*|\*)/.test(l)).join("\n");
assert.doesNotMatch(code, /process\.env\.(THESEUS|UTSUSHI)_SITE_/, "vite.host.config.js reads a SITE_ setting directly");
for (const name of ["SITE_OUT", "SITE_BASE", "SITE_SOURCEMAP_DIR"]) {
  assert.match(code, new RegExp(`siteEnv\\("${name}"\\)`), `vite.host.config.js: ${name} through siteEnv`);
}
// The gate test's build doesn't let an exported UTSUSHI_SITE_* override its THESEUS_SITE_*.
const gate = readFileSync(new URL("./hosted_gate_test.mjs", import.meta.url), "utf8");
assert.match(gate, /!k\.startsWith\("UTSUSHI_SITE_"\)/);
console.log("siteenv_test: ok");
