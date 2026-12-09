// Offline check of coverage.ts pickCoverage: ?cov=1 runs the coverage variant (which uploads the
// blocks a run reached) only in a browser whose visitor allowed such links (the telemetry notice's
// "Allow", telemetry.ts linkAllowed): someone else's link alone forces nothing. ?cov=0 always
// keeps it off. (Turn off, GPC and DNT: host.ts asks only while telemetry is on.)
// Run: node web/coverage_test.mjs (node 22)
import assert from "node:assert/strict";

if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-transform-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}

const store = new Map();
globalThis.localStorage = { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => store.set(k, String(v)), removeItem: (k) => store.delete(k) };
const { pickCoverage } = await import("./coverage.ts");

const forced = new URLSearchParams("?exe=sc_prog&cov=1");
store.set("theseus-cov-bucket", "50");
assert.equal(pickCoverage(forced, 5, false), false, "?cov=1 alone: the visitor's own draw (50, not under 5)");
assert.equal(pickCoverage(forced, 5, true), true, "?cov=1 in a browser that allowed it");
assert.equal(pickCoverage(new URLSearchParams("?cov=0"), 100, true), false, "?cov=0: off");
assert.equal(pickCoverage(new URLSearchParams(""), 5, false), false);
store.set("theseus-cov-bucket", "2");
assert.equal(pickCoverage(new URLSearchParams(""), 5, false), true, "the draw under the percentage");
console.log("coverage: ok");
