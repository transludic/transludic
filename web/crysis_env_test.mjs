// Offline check of the Crysis PROGRAMS entry in web/host.ts: web builds keep turn-based
// threading (no THESEUS_THREADS=parallel default in cry_prog.env).
// Run: node web/crysis_env_test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const host = readFileSync(new URL("./host.ts", import.meta.url), "utf8");
const start = host.indexOf('["cry_prog", {');
assert.notEqual(start, -1, "host.ts: cry_prog entry not found");
const end = host.indexOf("}] as [string, Program]", start);
assert.notEqual(end, -1, "host.ts: cry_prog entry end not found");
const entry = host.slice(start, end);

const envMatch = entry.match(/\benv:\s*\[([\s\S]*?)\n\s*\],/);
assert.ok(envMatch, "host.ts: cry_prog env array not found");

const pairs = [...envMatch[1].matchAll(/\[\s*"([^"]+)"\s*,\s*"([^"]*)"\s*\]/g)].map((m) => [m[1], m[2]]);
assert.ok(pairs.length > 0, "host.ts: cry_prog env array parsed empty");

const keys = new Map(pairs);
assert.equal(keys.get("THESEUS_NET"), "null", "host.ts: cry_prog keeps THESEUS_NET=null");
assert.equal(keys.get("THESEUS_CWD"), "C:\\\\Crysis\\\\Bin32", "host.ts: cry_prog keeps THESEUS_CWD");
assert.ok(!keys.has("THESEUS_THREADS"), `host.ts: cry_prog must not set THESEUS_THREADS (got ${keys.get("THESEUS_THREADS")})`);
assert.ok(!keys.has("UTSUSHI_THREADS"), `host.ts: cry_prog must not set UTSUSHI_THREADS (got ${keys.get("UTSUSHI_THREADS")})`);
console.log(`crysis_env_test: ok (${pairs.length} env defaults, no THESEUS_THREADS=parallel)`);
